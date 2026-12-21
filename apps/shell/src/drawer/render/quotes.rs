// SPDX-License-Identifier: MIT
use super::*;
use super::{
    super::focus::{reveal_picker_row, track_picker_focus, track_picker_focus_with},
    tray::Tray,
    turn::field_fill,
};
use crate::agent::quote_place::QuotePlace;
use crate::quote_card::{Actions, Button, Card, Excerpt, Keys, Parts, Report, Stop};

const PILL_HEIGHT: f32 = 34.;
const PILL_BUTTON: f32 = 26.;
const PILL_MARGIN: f32 = 8.;
const POPOVER_WIDTH: f32 = 380.;

use crate::quote_card::{ExcerptFit, quote_words};
pub(crate) use crate::quote_card::{preview_snippet, quote_preview};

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

pub(super) fn place_selection_actions(
    anchor: Bounds<Pixels>,
    source: Option<Bounds<Pixels>>,
    menu: (f32, f32),
    area: Bounds<Pixels>,
    height: Pixels,
) -> (f32, f32) {
    let (left, top) = place_in_rect(anchor, menu, area);
    if let Some(source) = source
        && px(top) < source.bottom()
        && px(top + menu.1) > source.top()
    {
        let (_, clear) = place_in_rect(anchor.union(&source), menu, area);
        if px(clear + menu.1) <= source.top() || px(clear) >= anchor.bottom() {
            return (left, clear);
        }
    }
    if px(top + menu.1) <= anchor.top() || px(top) >= anchor.bottom() {
        return (left, top);
    }
    let column = Bounds::from_corners(point(area.left(), px(0.)), point(area.right(), height));
    place_in_rect(anchor, menu, column)
}

/// The most staged quotes the tray shows before it folds the earlier ones away.
pub(crate) const TRAY_ROWS: usize = 4;
const ROW_HEIGHT: f32 = 48.;
const TILE: f32 = 40.;
pub(super) const TRAY_INSET: f32 = 8.;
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
/// open, and never less than its folded rows at the person's text size.
pub(crate) fn tray_height(height: f32, editing: bool, p: Palette) -> f32 {
    let folded = TRAY_ROWS as f32 * (f32::from(p.grow(ROW_HEIGHT)) + 2.);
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
        .id("staged-material")
        .debug_selector(|| "staged-material".into())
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

/// The width a staged row's quoted words wrap in, in a tray `width` wide:
/// what its insets, picture, pencil, Remove button and the edit button's
/// border leave at the text size of `p`.
pub(crate) fn staged_words_width(width: f32, p: Palette) -> f32 {
    width - 2. * TRAY_INSET - 4. - 3. - 26. - 2. - (2. + 2. * 3. + f32::from(p.grow(TILE)) + 8. + 8. + 14.)
}

/// A fill over the message box's own, towards the theme's line colour.
pub(super) fn tray_fill(p: Palette, strength: f32) -> u32 {
    style::mix(field_fill(p), p.line, (strength * 3.5).min(1.))
}

pub(super) fn open_quote_fill(p: Palette) -> u32 {
    tray_fill(p, 0.07)
}

impl AgentSurface {
    /// Tab or Shift+Tab while a quote's card is open but the keyboard is
    /// elsewhere: back to its comment, unless a picture covers the card.
    pub(super) fn step_quote_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_lightbox() {
            self.quote_card().focus_comment(window, cx);
            cx.notify();
        }
    }

    fn edit_action(
        &self,
        button: Button,
        p: Palette,
        report: &Report,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let card = self.quote_card();
        let handle = button.enabled.then(|| card.handle(button.stop, cx));
        let id = button.id.clone();
        let button = card
            .action(button, p, report, cx)
            .child(self.visible_control(id.into()));
        let Some(handle) = handle else {
            return button.on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default());
        };
        let (button, focus) = track_picker_focus_with(button, Some(&handle), window, cx);
        button.when(focus.reveal, |d| {
            d.child(reveal_picker_row(&[&self.quote_tray_scroll()]))
        })
    }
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
            quotable,
            extracted,
            anchor,
            source,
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
            .filter(|_| quotable && state.connected() && !state.is_busy() && !state.list_view())
            .and_then(|thread| {
                let quote = Box::new(crate::agent::controller::SideQuote {
                    preview: String::new(),
                    markdown: String::new(),
                    is_code: false,
                    code_language: None,
                    place: None,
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
        use super::super::selection::Copied;
        let measure = |text: &'static str, font: Font, size: Pixels| {
            let run = TextRun {
                len: text.len(),
                font,
                ..Default::default()
            };
            f32::from(
                window
                    .text_system()
                    .shape_line(text.into(), size, &[run], None)
                    .width()
                    .ceil(),
            )
        };
        let face = Font {
            weight: FontWeight::MEDIUM,
            ..p.interface.font()
        };
        let text_size = p.interface.px(style::SMALL);
        let button_width = |label| measure(label, face.clone(), text_size) + 16.;
        let copy_width = button_width("Copied") + 18.;
        let markdown_width = has_md.then(|| button_width("Copied Markdown"));
        let quote_width = quotable
            .then(|| button_width("Quote") + 17. + measure("Super+Q", literal_font(p.mono), p.mono.px(style::META)));
        let side_width = side_action.as_ref().map(|(label, _)| button_width(*label));
        let available = f32::from(area.size.width) - 2. * PILL_MARGIN;
        let mut line = 0.;
        let mut width = 0_f32;
        let button_height = f32::from(p.grow(PILL_BUTTON));
        let mut height = PILL_HEIGHT - PILL_BUTTON + button_height;
        for button in [Some(copy_width), markdown_width, quote_width, side_width]
            .into_iter()
            .flatten()
        {
            if line > 0. && line + 2. + button + 10. > available {
                height += button_height + 2.;
                line = 0.;
            }
            line += if line > 0. { 2. + button } else { button };
            width = width.max(line + 10.);
        }
        let (left, top) = place_selection_actions(anchor, source, (width, height), area, viewport.height);

        let button = |id: &str, label: &'static str, size: f32| {
            div()
                .id(SharedString::from(id.to_owned()))
                .relative()
                .role(Role::Button)
                .aria_label(label)
                .tab_index(0)
                .child(self.visible_control(id.into()))
                .flex_none()
                .h(px(button_height))
                .w(px(size))
                .border_1()
                .border_color(transparent_black())
                .focus(style::button_focus(p))
                .rounded(px(style::RADIUS_S))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.))
                .cursor_pointer()
                .font(face.clone())
                .text_size(text_size)
                .text_color(rgb(p.text))
                .hover(move |s| s.bg(rgb(style::hover_fill(p))))
        };
        let mut pill = div()
            .id("selection-pill")
            .debug_selector(|| "selection-pill".into())
            .absolute()
            .left(px(left))
            .top(px(top))
            .h(px(height))
            .w(px(width))
            .px(px(4.))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(p.elevated()))
            .border_1()
            .border_color(rgb(p.line))
            .shadow_md()
            .flex()
            .flex_wrap()
            .justify_center()
            .items_center()
            .gap(px(2.))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

        let (glyph, label) = if copied == Some(Copied::Text) {
            ("check", "Copied")
        } else {
            ("copy", "Copy")
        };
        pill = pill.child(activate_once(
            button("selection-copy", label, copy_width)
                .track_focus(&self.quote_selection().copy_focus)
                .child(icon(glyph, p.muted, 13.))
                .child(label),
            |this, _, cx| {
                this.copy_text_selection(false, cx);
            },
            cx,
        ));
        if let Some(width) = markdown_width {
            let label = if copied == Some(Copied::Markdown) {
                "Copied Markdown"
            } else {
                "Copy Markdown"
            };
            pill = pill.child(activate_once(
                button("selection-copy-md", label, width).child(label),
                |this, _, cx| {
                    this.copy_text_selection(true, cx);
                },
                cx,
            ));
        }
        let shortcut = div()
            .px(px(5.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(rgb(style::block_fill(p)))
            .border_1()
            .border_color(rgb(style::hairline(p)))
            .font(literal_font(p.mono))
            .text_size(p.mono.px(style::META))
            .text_color(rgb(p.muted))
            .child("Super+Q");
        if let Some(quote_width) = quote_width {
            pill = pill.child(activate_once(
                button("selection-quote", "Quote", quote_width)
                    .child("Quote")
                    .child(shortcut),
                |this, w, cx| {
                    this.close_thread_menu(cx);
                    this.open_quote_popover_from_selection(w, cx);
                },
                cx,
            ));
        }
        if let Some(((label, action), width)) = side_action.zip(side_width) {
            pill = pill.child(activate_once(
                button(&controls::control_id(&action), label, width)
                    .text_color(rgb(evidence::link_ink(p)))
                    .child(label),
                move |this, w, cx| {
                    if let Some(action) = this.with_selection_place(action.clone(), cx) {
                        this.action(action, w, cx);
                    }
                },
                cx,
            ));
        }
        Some(deferred(pill).with_priority(1))
    }

    /// Floating popover for adding or editing a comment on a quoted excerpt.
    pub(super) fn quote_popover_layer(
        &self,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Deferred> {
        let popover = self
            .quote_popover_snapshot()
            .filter(|popover| popover.editing_id.is_none())?;
        let viewport = window.viewport_size();
        let within: (f32, f32) = (viewport.width.into(), viewport.height.into());
        let selection = self.quote_selection();
        let frame = selection.last_frame.borrow();
        let saved = popover.resume_at.as_ref().filter(|saved| saved.viewport == viewport);
        let anchor = saved
            .map(|s| s.bounds)
            .or_else(|| selection.selection.as_ref().and_then(|sel| frame.selection_bounds(sel)));
        let area = saved
            .map(|s| s.area)
            .or_else(|| frame.area_for(anchor))
            .unwrap_or_else(|| {
                Bounds::from_corners(
                    point(px(0.), p.grow(AGENT_HEADER_HEIGHT)),
                    point(px(within.0), px(within.1)),
                )
            });
        let area_width: f32 = area.size.width.into();
        let width = POPOVER_WIDTH.min((area_width - 2. * PILL_MARGIN).max(240.));
        let grown = |designed: f32| f32::from(p.grow(designed));
        let mut card = Card {
            excerpt: Excerpt {
                text: if popover.place.is_some() {
                    popover.preview.clone()
                } else {
                    preview_snippet(&popover.preview, 220)
                },
                place: popover.place.clone(),
                code: popover.is_code,
            },
            code_language: popover.code_language,
            actions: Actions {
                confirm: "Add",
                open: None,
                enabled: true,
                hint: if width < grown(360.) {
                    "Shift+Enter for newline"
                } else {
                    "Enter to add  ·  Shift+Enter for newline"
                }
                .into(),
            },
            mark: Some(self.control_mark()),
            width,
            tallest: within.1 - 2. * PILL_MARGIN,
            ..Card::default()
        };
        let height = card.estimated_height(1, p);
        let (left, top) = if let Some(anchor) = anchor {
            let source = saved.and_then(|s| s.source).or_else(|| {
                selection
                    .selection
                    .as_ref()
                    .and_then(|sel| frame.quote_source_bounds(sel))
            });
            place_selection_actions(anchor, source, (width, height), area, viewport.height)
        } else {
            let area_left: f32 = area.left().into();
            let left = (area_left + (area_width - width) / 2.).max(area_left + PILL_MARGIN);
            let top = (within.1 - height - 120.).max(grown(AGENT_HEADER_HEIGHT) + PILL_MARGIN);
            (left, top)
        };
        let top = top.min(within.1 - height - PILL_MARGIN).max(PILL_MARGIN);
        let above = anchor.is_some_and(|anchor| px(top + height) <= anchor.top());
        card.room = if above { top + height } else { within.1 - top } - PILL_MARGIN;
        let report = self.quote_card_report(cx);
        let card = self
            .quote_card()
            .render(card, p, window, cx, report)
            .absolute()
            .left(px(left))
            .map(|card| {
                if above {
                    card.bottom(px(within.1 - top - height))
                } else {
                    card.top(px(top))
                }
            });

        let outside = |this: &mut Self, _: &gpui::MouseDownEvent, w: &mut Window, cx: &mut Context<Self>| {
            w.prevent_default();
            cx.stop_propagation();
            let field = this.quote_comment_entity();
            if field.read(cx).text().is_empty() && field.read(cx).comment_paste_status().is_none() {
                this.cancel_quote_popover(w, cx);
            } else {
                w.focus(&field.focus_handle(cx), cx);
            }
        };
        Some(
            deferred(
                div()
                    .id("quote-popover-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(rgba((p.canvas << 8) | 0x88))
                    .occlude()
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Left, cx.listener(outside))
                    .on_mouse_down(MouseButton::Right, cx.listener(outside))
                    .child(card),
            )
            .with_priority(2),
        )
    }
}

impl Tray<'_, '_> {
    pub(super) fn staged_quote_rows(
        &mut self,
        rows: &mut Vec<AnyElement>,
        controller: &AgentRenderSnapshot,
        width: f32,
        height: f32,
    ) {
        let staged = &controller.staged_quotes;
        let count = staged.len();
        let editing = self.surface.quote_editing_id();
        let editing_place = editing.and_then(|id| staged.iter().position(|quote| quote.id == id));
        let shown = tray_window(count, self.surface.quote_tray_unfolded(), editing_place);
        if count > 1 {
            let folds = count > TRAY_ROWS && editing_place.is_none_or(|place| place >= count - TRAY_ROWS);
            rows.push(
                self.quote_header(count, folds.then_some(shown.start))
                    .into_any_element(),
            );
        }
        for index in shown {
            let quote = &staged[index];
            rows.push(if editing == Some(quote.id) {
                self.surface
                    .open_quote_card(
                        quote,
                        width - 2. * (TRAY_INSET + OPEN_MARGIN) - 4.,
                        height,
                        self.palette,
                        self.window,
                        self.cx,
                    )
                    .into_any_element()
            } else {
                self.staged_quote_row(quote, index + 1, (width, height))
                    .into_any_element()
            });
        }
    }

    fn quote_header(&mut self, count: usize, fold: Option<usize>) -> Div {
        let p = self.palette;
        let fold = fold.map(|earlier| {
            let (label, name) = if earlier > 0 {
                let label = format!("Show {earlier} earlier");
                let noun = if earlier == 1 { "quote" } else { "quotes" };
                (format!("{label} {noun}"), label)
            } else {
                ("Show fewer quotes".to_string(), "Show fewer".to_string())
            };
            self.action("staged-quotes-fold".into(), label, |this, _, cx| {
                this.toggle_quote_tray(cx);
            })
            .min_w_0()
            .h(p.grow(26.))
            .px(px(6.))
            .text_color(rgb(p.text))
            .hover(move |s| s.bg(rgb(tray_fill(p, 0.14))))
            .child(
                div()
                    .debug_selector(|| "staged-quotes-fold-words".into())
                    .min_w_0()
                    .truncate()
                    .child(name),
            )
        });
        let clear = self.action("staged-quotes-clear".into(), "Clear quotes".into(), |this, w, cx| {
            this.remove_staged_quotes(AgentIntent::ClearQuotes, w, cx);
        });
        div()
            .flex_none()
            .w_full()
            .h(p.grow(26.))
            .pl(px(5.))
            .flex()
            .items_center()
            .justify_between()
            .text_size(p.interface.px(style::META))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(p.muted))
            .child(div().flex_none().child(format!("{count} quotes")))
            .children(fold)
            .child(
                clear
                    .flex_none()
                    .h(p.grow(26.))
                    .px(px(6.))
                    .text_size(p.interface.px(style::SMALL))
                    .text_color(rgb(p.text))
                    .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.09))))
                    .child("Clear quotes"),
            )
    }

    pub(super) fn quote_undo(&mut self, removed: usize, pinned: bool) -> Option<Div> {
        if removed == 0 {
            return None;
        }
        let p = self.palette;
        let removals = self.surface.quote_removals();
        let state = self.window.use_state(self.cx, |_, _| std::cell::Cell::new(None));
        let location = (removals, pinned);
        let reveal = state.read(self.cx).replace(Some(location)) != Some(location) && !pinned;
        let label = if removed == 1 {
            "Undo removing a quote".to_string()
        } else {
            format!("Undo removing {removed} quotes")
        };
        let undo = self.button("staged-quotes-undo".into(), label, |this, w, cx| {
            this.dispatch_intent(AgentIntent::RestoreQuotes, w, cx);
            this.focus_composer(w, cx);
        });
        let (undo, focus) = track_picker_focus_with(undo, Some(&self.surface.quotes.undo_focus), self.window, self.cx);
        Some(
            div()
                .flex_none()
                .relative()
                .h(p.grow(style::CONTROL))
                .when(reveal || (!pinned && focus.reveal), |bar| {
                    bar.child(reveal_picker_row(&[&self.scroll]))
                })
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
                    undo.debug_selector(|| "staged-quote-undo".into())
                        .h(p.grow(26.))
                        .px(px(8.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .hover(move |s| s.bg(rgb(tray_fill(p, 0.16))))
                        .child("Undo"),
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
                ),
        )
    }

    fn staged_quote_row(&mut self, quote: &agent::StagedQuote, number: usize, (width, height): (f32, f32)) -> Div {
        let p = self.palette;
        let q_id = quote.id;
        let q_edit = quote.clone();
        let (quoted, comment) = quote_lines(quote);
        let wraps = !matches!(quoted, QuoteLine::Source(_));
        let (words, mono) = match quoted {
            QuoteLine::Excerpt(words) | QuoteLine::Source(words) => (words, false),
            QuoteLine::Code(words) => (words, true),
        };
        let around = quote
            .source
            .as_ref()
            .and_then(|source| source.thread.as_ref())
            .filter(|_| wraps)
            .map(|place| (place, quote.preview.as_str()));
        let shown = around.as_ref().map_or_else(
            || words.clone(),
            |(place, _)| {
                let quoted = quote_preview(&quote.preview, None, 240);
                format!("{}{quoted}{}", place.shown_before(), place.shown_after())
            },
        );
        let description = comment
            .as_deref()
            .map_or_else(|| shown.clone(), |c| format!("{shown} · {c}"));
        let edit = self
            .action(
                format!("staged-quote:{q_id}"),
                format!("Edit quote {number}"),
                move |this, w, cx| {
                    this.close_thread_menu(cx);
                    this.edit_staged_quote(&q_edit, w, cx);
                },
            )
            .aria_description(description.clone())
            .flex_1()
            .min_w_0()
            .min_h(p.grow(ROW_HEIGHT))
            .p(px(3.))
            .gap(px(8.))
            .hover(move |s| s.bg(rgb(tray_fill(p, 0.06))))
            .child(self.surface.staged_quote_tile(quote, p, self.cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .when(around.is_none(), gpui::Styled::text_ellipsis)
                            .when(wraps && around.is_none(), |d| d.line_clamp(2))
                            .text_size(p.interface.px(style::SMALL))
                            .when(mono, |d| d.font(literal_font(p.mono)).text_size(p.mono.px(style::META)))
                            .line_height(p.interface.line(16.))
                            .text_color(rgb(p.muted))
                            .child(match &around {
                                Some((place, quoted)) => {
                                    let fit = ExcerptFit {
                                        ground: field_fill(p),
                                        size: if mono {
                                            p.mono.px(style::META)
                                        } else {
                                            p.interface.px(style::SMALL)
                                        },
                                        width: staged_words_width(width, p),
                                        lines: 3,
                                    };
                                    quote_words(place, quoted, mono, fit, p, self.window).into_any_element()
                                }
                                None => words.into_any_element(),
                            }),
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
            .child(icon("pencil", p.muted, 14.).flex_none());
        let remove = self
            .button(
                format!("staged-quote-remove-{q_id}"),
                format!("Remove quote {number}"),
                move |this, w, cx| {
                    this.remove_staged_quotes(
                        AgentIntent::RemoveQuote {
                            id: q_id,
                            comment: None,
                        },
                        w,
                        cx,
                    );
                },
            )
            .aria_description(description)
            .flex_none()
            .size(px(26.))
            .justify_center()
            .hover(move |s| s.bg(rgb(tray_fill(p, 0.14))))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Remove quote", p)).into())
            .child(icon("close", p.muted, 12.));
        let (remove, focus) = track_picker_focus(remove, self.window, self.cx);
        let show_row = height >= f32::from(p.grow(80.));
        div()
            .flex_none()
            .w_full()
            .flex()
            .relative()
            .when(focus.reveal && show_row, |d| {
                d.child(reveal_picker_row(&[&self.scroll]))
            })
            .items_center()
            .gap(px(2.))
            .pr(px(3.))
            .child(edit)
            .child(remove.when(focus.reveal && !show_row, |d| {
                d.child(reveal_picker_row(&[&self.scroll]))
            }))
    }
}

impl AgentSurface {
    /// The square at the head of a staged quote's row: its first picture, or
    /// a mark for quoted words or code.
    fn staged_quote_tile(&self, quote: &agent::StagedQuote, p: Palette, cx: &mut Context<Self>) -> Div {
        let tile = div()
            .debug_selector(|| "staged-quote-tile".into())
            .flex_none()
            .relative()
            .size(p.grow(TILE))
            .rounded(px(4.));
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

    /// A staged quote opened where it sits: where it came from, what it
    /// quotes in full, and its comment to change.
    fn open_quote_card(
        &self,
        quote: &agent::StagedQuote,
        width: f32,
        height: f32,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let q_id = quote.id;
        let place = quote.source.as_ref().and_then(|source| source.thread.as_ref());
        let from = match place {
            Some(place) => self.quote_source_link(place, q_id, p, window, cx),
            None => {
                let label = quote
                    .source
                    .as_ref()
                    .map_or_else(|| "This thread".to_string(), agent::QuoteSource::card_label);
                div()
                    .id("staged-quote-source")
                    .role(Role::Label)
                    .aria_label(format!("Source, {label}"))
                    .min_w_0()
                    .text_ellipsis()
                    .child(label)
                    .into_any_element()
            }
        };
        let words = quote_preview(&quote.preview, quote.source.as_ref(), 420);
        let beside = height >= 100.
            && words.is_empty()
            && matches!(quote.images.as_slice(), [image]
                if picture_size(image.width, image.height, 96.).0 + 8. + f32::from(p.grow(144.))
                    <= width - 2. * OPEN_INSET);
        let removable = picture_removable(quote);
        let grown = |designed: f32| f32::from(p.grow(designed));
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

        let area = window.viewport_size();
        let marker = window.use_state(cx, |_, _| std::cell::Cell::new(None));
        let focused = self.quote_comment_focused(window, cx);
        let key = (
            q_id,
            area,
            height,
            self.quote_comment_entity().read(cx).cursor_offset(),
            focused,
        );
        let reveal = marker.read(cx).replace(Some(key)) != Some(key) && focused;
        let field = self
            .quote_card()
            .field(p, window, cx)
            .debug_selector(|| "staged-quote-comment".into())
            .max_h(px(height - 4.))
            .relative()
            .when(reveal, |d| {
                d.child(reveal_picker_row(&[&self.quote_tray_scroll()]).bottom(px(-8.) - p.grow(style::CONTROL)))
            })
            .py(px(if height < grown(48.) { 1. } else { 7. }))
            .min_h(px(grown(36.).min(height - 4.)))
            .rounded(px(style::RADIUS_S));

        let (media, field) = if beside {
            let row = div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(pictures)
                .child(field.flex_1().min_w_0().min_h(px(96_f32.min(height - 4.))));
            (Some(row), None)
        } else {
            ((!quote.images.is_empty()).then_some(pictures), Some(field.w_full()))
        };

        let report = self.quote_card_report(cx);
        let paste_status = self.quote_comment_entity().read(cx).comment_paste_status();
        let language = quote.code_language.as_ref().filter(|_| paste_status.is_none());
        let fill = open_quote_fill(p);
        let parts = Parts {
            source: place
                .and_then(|place| self.quote_source_target(place, cx))
                .is_some_and(|(_, opens)| opens),
            remove: true,
            disabled: self.quote_card().pasting(cx),
            ..Parts::default()
        };
        let keys = Keys {
            covered: self.has_lightbox(),
            ..Keys::for_parts(&parts)
        };
        let card = div()
            .id(SharedString::from(format!("staged-quote-open-{q_id}")))
            .debug_selector(|| "staged-quote-open".into())
            .track_focus(self.quote_card().card_focus())
            .map(tray_row_frame)
            .mx(px(OPEN_MARGIN))
            .p(px(OPEN_INSET))
            .rounded(px(style::RADIUS_M))
            .bg(rgb(fill))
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
                        .text_size(p.interface.px(style::SMALL))
                        .text_color(rgb(p.muted))
                        .children(paste_status.map(|status| {
                            div()
                                .id("staged-quote-paste")
                                .role(Role::Status)
                                .aria_label(status)
                                .flex_none()
                                .text_color(rgb(self.quote_card().hint_ink(p, fill, cx)))
                                .child(status)
                        }))
                        .when(paste_status.is_some(), |row| row.child("·"))
                        .child(from)
                        .when_some(language, |row, language| {
                            row.child(
                                div()
                                    .max_w(relative(0.5))
                                    .min_w_0()
                                    .text_ellipsis()
                                    .px(px(5.))
                                    .rounded(px(4.))
                                    .bg(rgb(tray_fill(p, 0.14)))
                                    .font(literal_font(p.mono))
                                    .text_size(p.mono.px(style::META))
                                    .text_color(rgb(p.muted))
                                    .child(language.clone()),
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
                        .when(place.is_none(), |d| d.line_clamp(4).text_ellipsis())
                        .child(match place {
                            Some(place) => {
                                let fit = ExcerptFit {
                                    ground: tray_fill(p, 0.07),
                                    size: if quote.is_code {
                                        p.mono.px(style::SMALL)
                                    } else {
                                        p.interface.px(style::SMALL)
                                    },
                                    width: width - 2. * OPEN_INSET - 12.,
                                    lines: 4,
                                };
                                quote_words(place, &quote.preview, quote.is_code, fit, p, window).into_any_element()
                            }
                            None => words.into_any_element(),
                        }),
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
                        self.edit_action(
                            Button::new(Stop::Remove, "staged-quote-open-remove", "Remove quote"),
                            p,
                            &report,
                            window,
                            cx,
                        )
                        .ml(px(-8.))
                        .text_color(rgb(p.muted))
                        .hover(move |s| s.text_color(rgb(p.danger)).bg(rgb(tray_fill(p, 0.16)))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                self.edit_action(
                                    Button::new(Stop::Cancel, "staged-quote-open-cancel", "Cancel"),
                                    p,
                                    &report,
                                    window,
                                    cx,
                                )
                                .bg(rgb(tray_fill(p, 0.16)))
                                .text_color(rgb(p.text))
                                .hover(move |s| s.bg(rgb(tray_fill(p, 0.24))))
                                .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Esc", p)).into()),
                            )
                            .child(
                                self.edit_action(
                                    Button::new(Stop::Confirm, "staged-quote-open-save", "Save")
                                        .enabled(!parts.disabled)
                                        .ink(field_fill(p)),
                                    p,
                                    &report,
                                    window,
                                    cx,
                                )
                                .px(px(13.))
                                .bg(rgb(p.text))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(field_fill(p)))
                                .focus(move |s| s.border_dashed().border_color(rgb(field_fill(p))))
                                .when(!parts.disabled, |b| {
                                    b.hover(|s| s.opacity(0.9))
                                        .tooltip(move |_, cx| cx.new(|_| style::Tip::new("Enter", p)).into())
                                }),
                            ),
                    ),
            );
        self.quote_card().keys(card, keys, report, window, cx)
    }

    fn quote_source_link(
        &self,
        place: &QuotePlace,
        q_id: u64,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let named = |name: String, status: Option<&'static str>| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.))
                .text_size(p.interface.px(style::SMALL))
                .child(div().min_w_0().text_ellipsis().child(name))
                .when_some(status, |row, status| {
                    row.child(
                        div()
                            .flex_none()
                            .debug_selector(|| "staged-quote-source-status".into())
                            .text_color(rgb(p.muted))
                            .child(format!("● {status}")),
                    )
                })
        };
        let Some((name, opens)) = self.quote_source_target(place, cx) else {
            return named(place.name().to_string(), Some("Unavailable"))
                .text_color(rgb(p.muted))
                .into_any_element();
        };
        if !opens {
            let label = format!("Source, {name}");
            return named(name, None)
                .id("staged-quote-source")
                .role(Role::Label)
                .aria_label(label)
                .text_color(rgb(p.muted))
                .into_any_element();
        }
        let id = format!("staged-quote-source-{q_id}");
        let label = format!("Open {name}");
        let link = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(|| "staged-quote-source".into())
            .role(Role::Link)
            .aria_label(label.clone())
            .relative()
            .min_w_0()
            .min_h(p.grow(18.) + px(8.))
            .my(px(-4.))
            .ml(px(-5.))
            .px(px(5.))
            .flex()
            .items_center()
            .rounded(px(style::RADIUS_S))
            .border_1()
            .border_color(transparent_black())
            .focus(style::button_focus(p))
            .text_color(rgb(super::evidence::link_ink(p)))
            .hover(move |s| s.text_color(rgb(p.text)))
            .tooltip(move |_, cx| cx.new(|_| style::Tip::new(label.clone(), p)).into())
            .child(named(name, None))
            .child(self.visible_control(id));
        let card = self.quote_card();
        let handle = card.handle(Stop::Source, cx);
        let link = card.stop(link, Stop::Source, &self.quote_card_report(cx), cx);
        let (link, focus) = track_picker_focus_with(link, Some(&handle), window, cx);
        link.when(focus.reveal, |d| {
            d.child(reveal_picker_row(&[&self.quote_tray_scroll()]))
        })
        .into_any_element()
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
