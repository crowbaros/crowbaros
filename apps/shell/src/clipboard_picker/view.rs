// SPDX-License-Identifier: MIT

use super::{Kind, MAX_ROWS, Operation, Picker, ROW_GAP, ROW_HEIGHT, Row};
use crate::{
    model::Popover,
    theme::Palette,
    ui::{Close, Edges, LayerArea, Next, Previous, hint},
};
use crowbar_theme::typography::TextSize;
use crowbar_ui::Icon;
use crowbar_ui::{
    TextInput,
    compact::{shortcut, signal},
};
use gpui::{prelude::*, *};

pub(super) const FOOTER: f32 = 38.;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Layout {
    top: f32,
    width: f32,
    title: f32,
    search: f32,
    footer: f32,
    compact: bool,
    text: TextSize,
    pub(super) row: f32,
    pub(super) rows: usize,
}

impl Layout {
    pub(super) fn fit(size: Size<Pixels>, kind: Kind, edges: impl Into<Edges>) -> Self {
        let edges = edges.into();
        let text = edges.text;
        let area = LayerArea::new(size).between(edges);
        let grow = |designed| text.grow(designed);
        let compact = area.height < grow(256.) || area.width < grow(360.);
        let (title, search, row, footer, margin, room) = if compact {
            if kind == Kind::History {
                (grow(32.), grow(30.), grow(28.), 2., 8., 4.)
            } else {
                (0., grow(34.), grow(28.), grow(30.), 8., 4.)
            }
        } else if area.height < grow(512.) {
            (grow(48.), grow(40.), grow(ROW_HEIGHT), grow(FOOTER), 12., 16.)
        } else {
            (grow(56.), grow(48.), grow(ROW_HEIGHT), grow(FOOTER), 12., 16.)
        };
        let width = area.width_inside(margin, grow(520.));
        let fixed = title + search + footer + if compact { 0. } else { 8. };
        let stride = row + ROW_GAP;
        let rows = area.rows(fixed + room, stride, MAX_ROWS);
        let top = area.centered_top(fixed + rows as f32 * stride);
        Self {
            top,
            width,
            title,
            search,
            row,
            footer,
            compact,
            text,
            rows,
        }
    }

    fn holds(self, designed: f32) -> bool {
        self.width >= self.text.grow(designed)
    }

    pub(super) fn placeholder(self, kind: Kind) -> &'static str {
        match (kind, self.compact) {
            (Kind::History, true) => "Search clipboard…",
            (Kind::Characters, true) => "Search characters…",
            (Kind::History, false) => "Search copied text…",
            (Kind::Characters, false) => "Search names or keywords…",
        }
    }
}

impl Picker {
    fn title(&self) -> &'static str {
        if self.kind == Kind::History {
            "Clipboard history"
        } else {
            "Characters & emoji"
        }
    }

    fn count(&self) -> String {
        let total = self.rows.len();
        if self.layout.rows == 1 && total > 1 {
            format!("{} of {total}", self.first + 1)
        } else if total > self.layout.rows {
            format!("{}–{} of {total}", self.first + 1, self.first + self.layout.rows)
        } else if total == 1 {
            "1 result".into()
        } else {
            format!("{total} results")
        }
    }

    fn history_summary(&self, p: Palette, w: &Window, cx: &App) -> Stateful<Div> {
        let (text, spoken) = if self.input.read(cx).is_composing() {
            ("Finish typing".into(), "Finish typing to choose".into())
        } else if self.action_focus.is_focused(w) && self.history.pending.is_none() {
            let hint = if self.history.failed.is_some() {
                "Enter to retry"
            } else {
                "Enter clears all"
            };
            (hint.into(), hint.into())
        } else if let Some(status) = self.history.status().filter(|_| !self.rows.is_empty()) {
            let short = match (self.history.pending, self.history.failed) {
                (Some(Operation::Read), _) => "Refreshing…",
                (Some(Operation::Clear), _) => "Clearing…",
                (_, Some(Operation::Clear)) => "Clear unconfirmed",
                _ => "Refresh failed",
            };
            (short.into(), status.into())
        } else if self.selected == super::Selection::Lost && !self.rows.is_empty() {
            ("Choose again".into(), "Selection removed".into())
        } else if self.rows.is_empty() {
            ("Clipboard".into(), self.title().to_owned())
        } else {
            let count = self.count();
            (count.clone(), count)
        };
        div()
            .id("history-summary")
            .role(Role::Status)
            .aria_label(spoken)
            .h(p.grow(15.))
            .text_size(p.interface.px(12.))
            .line_height(p.interface.line(15.))
            .font_weight(p.interface.emphasis())
            .text_ellipsis()
            .child(text)
    }

    fn header(&self, layout: &Layout, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let revision = self.revision;
        let heading = if layout.compact {
            self.history_summary(p, w, cx)
        } else {
            div()
                .id("picker-title")
                .role(Role::Heading)
                .aria_label(self.title())
                .text_size(p.interface.px(if layout.holds(350.) { 16. } else { 15. }))
                .line_height(p.interface.line(21.))
                .font_weight(p.interface.emphasis())
                .text_ellipsis()
                .child(self.title())
        };
        div()
            .flex()
            .h(px(layout.title))
            .pl(px(if layout.compact { 10. } else { 16. }))
            .pr(px(if layout.compact { 5. } else { 16. }))
            .items_center()
            .justify_between()
            .gap(px(if layout.compact { 4. } else { 8. }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(heading)
                    .when(self.kind == Kind::History, |d| {
                        d.child(
                            div()
                                .id("history-retention")
                                .role(Role::Label)
                                .aria_label("Clears on lock")
                                .whitespace_nowrap()
                                .text_color(rgb(p.muted))
                                .text_size(p.interface.px(11.5))
                                .line_height(p.interface.line(15.))
                                .child("Clears on lock"),
                        )
                    }),
            )
            .when_some(self.action(), |d, op| {
                let label = match op {
                    Operation::Clear => "Clear history",
                    Operation::Read => "Retry",
                };
                let enabled = self.history.pending.is_none() && !self.input.read(cx).is_composing();
                let focused = self.action_focus.is_focused(w);
                d.child(
                    div()
                        .id(("history-action", revision))
                        .role(Role::Button)
                        .aria_label(label)
                        .track_focus(&self.action_focus)
                        .aria_disabled(!enabled)
                        .h(p.grow(29.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .rounded(px(7.))
                        .px(px(if layout.compact { 5. } else { 9. }))
                        .text_size(p.interface.px(12.5))
                        .font_weight(p.interface.emphasis())
                        .border_2()
                        .border_color(if focused {
                            rgb(signal(p.ui)).into()
                        } else {
                            transparent_black()
                        })
                        .when(focused, |d| d.bg(rgb(p.surface)))
                        .when(!enabled, |d| d.opacity(0.5))
                        .when(enabled, |d| {
                            d.cursor_pointer()
                                .hover(move |s| s.bg(rgb(p.surface)))
                                .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                                    if !event.is_keyboard() && event.click_count() == 1 && this.revision == revision {
                                        this.activate(op, w, cx);
                                    }
                                }))
                        })
                        .child(label),
                )
            })
    }

    fn search(&self, layout: &Layout, p: Palette, cx: &mut Context<Self>) -> Div {
        let revision = self.revision;
        div()
            .h(px(layout.search))
            .flex()
            .items_center()
            .gap(px(if layout.compact { 4. } else { 9. }))
            .pl(px(if layout.compact { 10. } else { 18. }))
            .pr(px(if layout.compact { 6. } else { 12. }))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    w.focus(&this.input.focus_handle(cx), cx);
                }),
            )
            .child(p.icon(Icon::Search, p.muted, if layout.compact { 16. } else { 18. }))
            .child(div().flex_1().min_w_0().child(self.input.clone()))
            .when(!self.query.is_empty(), |d| {
                let reset = div()
                    .id(("reset-search", revision))
                    .role(Role::Button)
                    .aria_label("Reset search")
                    .size(px(28.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child(p.icon(Icon::Close, p.muted, 15.))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if this.revision == revision && !this.input.read(cx).is_composing() {
                            this.input.update(cx, TextInput::clear);
                            w.focus(&this.input.focus_handle(cx), cx);
                        }
                    }));
                d.child(hint(reset, "Reset search".into(), p))
            })
    }

    fn row(&self, i: usize, p: Palette, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = self.rows[i];
        let text = self.text(row);
        let (label, detail, spoken) = match row {
            Row::Copy(_) => {
                let count = text.chars().count();
                let detail = if count == 1 {
                    "1 character".into()
                } else {
                    format!("{count} characters")
                };
                let preview: String = text
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(160)
                    .collect();
                let label = if preview.is_empty() {
                    "Whitespace".into()
                } else {
                    preview
                };
                let spoken = format!("Clipboard item {}, {detail}", i + 1);
                (label, detail, spoken)
            }
            Row::Character(symbol) => (symbol.name.into(), symbol.category.into(), symbol.name.to_owned()),
        };
        let compact = self.layout.compact;
        let show_detail = self.layout.holds(306.)
            && (i == self.first
                || !matches!((self.rows[i - 1], row), (Row::Character(a), Row::Character(b)) if a.category == b.category));
        let ready = self.history.can_copy();
        let selected = self.selected.index() == Some(i) && !self.action_focus.is_focused(w) && ready;
        let color = signal(p.ui);
        let revision = self.revision;
        let first = self.first;
        div()
            .id(("picker-row", i))
            .role(Role::ListBoxOption)
            .aria_label(spoken)
            .aria_selected(selected)
            .aria_disabled(!ready)
            .h(px(self.layout.row))
            .flex_none()
            .px(px(if compact { 8. } else { 10. }))
            .flex()
            .items_center()
            .gap(px(if compact { 6. } else { 10. }))
            .rounded(px(8.))
            .overflow_hidden()
            .when(selected, |d| d.bg(rgb(crowbar_theme::mix(p.canvas, color, 0.11))))
            .when(!selected && ready, |d| d.hover(move |s| s.bg(rgb(p.surface))))
            .when(!ready, |d| d.opacity(0.58))
            .when(self.kind == Kind::Characters, |d| {
                d.child(
                    div()
                        .w(p.grow(if compact { 24. } else { 34. }))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(p.interface.px(if compact { 20. } else { 24. }))
                        .when(compact, |d| d.line_height(p.interface.line(26.)))
                        .when(detail == "Emoji", |d| d.font_family("Noto Color Emoji"))
                        .when(selected && detail != "Emoji", |d| d.text_color(rgb(color)))
                        .child(text.to_owned()),
                )
            })
            .child(
                div()
                    .debug_selector(|| "Picker result name".into())
                    .flex_1()
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(p.interface.px(13.5))
                    .when(selected, |d| d.font_weight(p.interface.emphasis()))
                    .child(label),
            )
            .when(show_detail, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(p.interface.px(11.5))
                        .text_color(rgb(p.muted))
                        .child(detail),
                )
            })
            .when(ready, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                        if event.click_count() == 1 && this.revision == revision && this.first == first {
                            this.copy(i, w, cx);
                        }
                    }))
            })
    }

    fn empty(&self, p: Palette) -> Stateful<Div> {
        let label = self.history.status().unwrap_or_else(|| {
            if self.kind == Kind::History && self.history.items.is_empty() {
                "Nothing copied yet"
            } else {
                "No matches"
            }
        });
        div()
            .id("picker-empty")
            .role(Role::Status)
            .aria_label(label)
            .h(px(self.layout.row))
            .px(px(12.))
            .rounded(px(8.))
            .bg(rgb(p.surface))
            .flex()
            .items_center()
            .font_weight(p.interface.emphasis())
            .child(div().debug_selector(|| "Picker message".into()).child(label))
    }

    fn footer(&self, layout: &Layout, p: Palette, w: &Window, cx: &App) -> Div {
        let total = self.rows.len();
        let bar = div()
            .h(px(layout.footer))
            .px(px(if layout.compact { 10. } else { 14. }))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted));
        if self.input.read(cx).is_composing() {
            let hint = "Finish typing to choose";
            return bar.child(
                div()
                    .id("picker-composing")
                    .role(Role::Status)
                    .aria_label(hint)
                    .child(hint),
            );
        }
        if self.action_focus.is_focused(w) && self.history.pending.is_none() {
            let action = if self.history.failed.is_some() {
                "retry"
            } else {
                "clear all"
            };
            return bar
                .child(shortcut("Enter", action, p.ui))
                .child(shortcut("Tab", "search", p.ui));
        }
        if let Some(status) = self.history.status() {
            return bar
                .when(total > 0, |d| {
                    d.child(
                        div()
                            .id("history-status")
                            .role(Role::Status)
                            .aria_label(status)
                            .text_ellipsis()
                            .child(status),
                    )
                })
                .when(self.history.failed.is_some(), |d| {
                    d.child(shortcut("Tab", "retry", p.ui))
                })
                .when(total == 0 || layout.holds(375.) || self.history.failed.is_none(), |d| {
                    d.child(shortcut("Esc", "close", p.ui))
                });
        }
        if total == 0 {
            let hint = match self.kind {
                Kind::History if self.history.items.is_empty() => "Copy text in an app to keep it here.",
                Kind::History => "Try different text or reset the search.",
                Kind::Characters if !layout.holds(286.) => "Try another name.",
                Kind::Characters => "Try another name or keyword.",
            };
            return bar
                .child(div().min_w_0().text_ellipsis().child(hint))
                .when(layout.holds(355.), |d| d.child(shortcut("Esc", "close", p.ui)));
        }
        if self.selected == super::Selection::Lost {
            return bar
                .child("Selection removed")
                .child(shortcut("↑ ↓", "choose", p.ui))
                .when(layout.holds(355.), |d| d.child(shortcut("Esc", "close", p.ui)));
        }
        let count = self.count();
        bar.child(
            div()
                .id("picker-count")
                .role(Role::Status)
                .aria_label(count.clone())
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .child(count),
        )
        .when(total > 1 && layout.holds(355.), |d| {
            d.child(shortcut("↑ ↓", "choose", p.ui))
        })
        .child(shortcut("Enter", "copy", p.ui))
        .when(layout.holds(286.), |d| d.child(shortcut("Esc", "close", p.ui)))
    }
}

impl Render for Picker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let layout = Layout::fit(w.viewport_size(), self.kind, p);
        self.input.update(cx, |input, cx| {
            input.set_palette(p.ui);
            if layout.compact != self.layout.compact {
                input.set_placeholder(layout.placeholder(self.kind), cx);
            }
        });
        if self.layout != layout {
            self.layout = layout;
            self.reveal();
            self.wheel_delta = 0.;
            self.revision += 1;
        }
        let revision = self.revision;
        let mut body = div()
            .id(("picker-body", revision))
            .px(px(if layout.compact { 6. } else { 8. }))
            .when(!layout.compact, |d| d.pt(px(8.)))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));
        if self.rows.is_empty() {
            body = body.child(self.empty(p));
        } else {
            body = body
                .role(Role::ListBox)
                .aria_label(if self.kind == Kind::History {
                    "Copied text"
                } else {
                    "Characters"
                })
                .children(
                    (self.first..self.rows.len())
                        .take(layout.rows)
                        .map(|i| self.row(i, p, w, cx)),
                );
        }
        let panel = div()
            .id("picker-panel")
            .debug_selector(|| "Picker panel".into())
            .role(Role::Dialog)
            .aria_label(self.title())
            .w(px(layout.width))
            .flex()
            .flex_col()
            .rounded(px(13.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgba((p.text << 8) | 0x24))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(move |this, event, w, cx| {
                if this.revision == revision {
                    this.scroll(event, w, cx);
                }
            }))
            .when(layout.title > 0., |d| d.child(self.header(&layout, p, w, cx)))
            .child(self.search(&layout, p, cx))
            .child(body)
            .when(layout.compact && self.kind == Kind::History, |d| {
                d.pb(px(layout.footer))
            })
            .when(!layout.compact || self.kind != Kind::History, |d| {
                d.child(self.footer(&layout, p, w, cx))
            });
        div()
            .id("picker-backdrop")
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(layout.top))
            .bg(rgba(0x080d1270))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .text_color(rgb(p.text))
            .key_context("ClipboardPicker")
            .on_action(cx.listener(|this, _: &Next, w, cx| this.step(1, w, cx)))
            .on_action(cx.listener(|this, _: &Previous, w, cx| this.step(-1, w, cx)))
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}
